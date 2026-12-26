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
//! Each thing is taken whole or not at all, in that order. One there is no
//! room for is left out and the next is taken where there is room for it, and
//! the graph then says that it is truncated. What bounds it is how many nodes
//! and how many edges its schema allows, and `RESOURCE_CEILING` from the
//! second link out on.
//!
//! The graph database is written after the record, by the Weaver. A resource
//! the record holds and the graph database does not is waited for, and one
//! the graph database never comes to hold is the graph behind the views, and
//! not a missing resource.

use std::collections::HashSet;
use std::fmt;
use std::future::ready;
use std::time::Duration;

use xynolog::annotations::{entity_types, target_source};
use xynolog::resources::resource_entity_types;
use xynolog::types::{
    Annotation, GraphAnnotationNode, GraphResourceNode, KnowledgeGraph, KnowledgeGraphEdgesItem,
    KnowledgeGraphNodesItem, ResourceDescriptor, ResourceId,
};
use xynolog_graph::store::{GraphError, GraphReader, Reference};
use xynolog_service::follower::RecordUnread;

use crate::bounds::most_items;
use crate::grace::described_if_readable;
use crate::reads::{Degraded, Projection, Record, Unsignalled, WeaveWaits};
use crate::said;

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

/// The longest a build waits for the graph database to hold its resource:
/// the wait for the signal, and every pause after it.
pub const LONGEST_WAIT: Duration = {
    let mut whole = SIGNAL_WITHIN;
    let mut at = 0;
    while at < PAUSES.len() {
        whole = whole.saturating_add(PAUSES[at]);
        at += 1;
    }
    whole
};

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

/// The name and the entity types a resource's node states.
struct Named {
    label: String,
    types: Vec<String>,
}

impl Named {
    fn of(resource: &ResourceDescriptor) -> Named {
        Named {
            label: resource.name.clone(),
            types: resource_entity_types(resource).to_vec(),
        }
    }
}

/// What the graph takes whole or not at all: the nodes it states, and the
/// edges between them and what the graph has.
struct Thing {
    /// The resource it reaches, which may be a node already.
    resource: ResourceId,
    annotation: Option<Annotation>,
    edges: Vec<KnowledgeGraphEdgesItem>,
    /// Whether it was found beyond the first link out.
    further: bool,
}

fn edge(
    source: &str,
    target: &str,
    kind: &str,
    bidirectional: Option<bool>,
) -> KnowledgeGraphEdgesItem {
    KnowledgeGraphEdgesItem {
        bidirectional,
        ..KnowledgeGraphEdgesItem::new(source, target, kind)
    }
}

/// The two ends of an edge, from the one to the other.
type Ends = (String, String);

/// A knowledge graph as it is built: a thing is a node once, and keeps the
/// name it was first given. What bounds it is decided in `has_room_for`, and
/// nothing is added but by `take`.
struct Built {
    most_nodes: usize,
    most_edges: usize,
    nodes: Vec<KnowledgeGraphNodesItem>,
    edges: Vec<KnowledgeGraphEdgesItem>,
    /// Each resource that is a node, in the order it became one.
    resources: Vec<ResourceId>,
    /// Whether a bound kept anything out.
    truncated: bool,
    seen: HashSet<String>,
    /// The two ends of each link, and of each that goes both ways.
    linked: HashSet<Ends>,
    both_ways: HashSet<Ends>,
}

impl Built {
    /// A graph that has the resource it is built around, and nothing else.
    fn around(main: &ResourceDescriptor) -> Built {
        let mut built = Built {
            most_nodes: most_items::<KnowledgeGraph>("nodes"),
            most_edges: most_items::<KnowledgeGraph>("edges"),
            nodes: Vec::new(),
            edges: Vec::new(),
            resources: Vec::new(),
            truncated: false,
            seen: HashSet::new(),
            linked: HashSet::new(),
            both_ways: HashSet::new(),
        };
        built.resource(main.id.clone(), Named::of(main));
        built
    }

    fn holds(&self, node: &str) -> bool {
        self.seen.contains(node)
    }

    /// Whether the graph may take a thing whole. A resource that is a node
    /// already takes no room.
    fn has_room_for(&self, thing: &Thing) -> bool {
        let adds_a_resource = !self.holds(thing.resource.as_str());
        if thing.further && adds_a_resource && self.resources.len() >= RESOURCE_CEILING {
            return false;
        }
        let nodes = usize::from(adds_a_resource) + usize::from(thing.annotation.is_some());
        self.nodes.len() + nodes <= self.most_nodes
            && self.edges.len() + thing.edges.len() <= self.most_edges
    }

    /// Take a thing whole: the resource it reaches, its annotation, and then
    /// its edges. One there is no room for is left out whole, and that is
    /// noted. One whose annotation is a node already is in the graph.
    ///
    /// `naming` is what the node of its resource states. It is awaited only
    /// for a thing that is taken and whose resource is no node yet: what is
    /// left out is never read.
    async fn take(&mut self, thing: Thing, naming: impl Future<Output = Named>) {
        if let Some(annotation) = &thing.annotation
            && self.holds(annotation.id.as_str())
        {
            return;
        }
        if !self.has_room_for(&thing) {
            self.truncated = true;
            return;
        }
        if !self.holds(thing.resource.as_str()) {
            self.resource(thing.resource, naming.await);
        }
        if let Some(annotation) = thing.annotation {
            self.annotation(annotation);
        }
        for edge in thing.edges {
            self.edge(edge);
        }
    }

    fn resource(&mut self, resource_id: ResourceId, named: Named) {
        self.seen.insert(resource_id.to_string());
        self.nodes.push(KnowledgeGraphNodesItem::GraphResourceNode(
            GraphResourceNode {
                entity_types: Some(named.types),
                ..GraphResourceNode::new(resource_id.clone(), named.label)
            },
        ));
        self.resources.push(resource_id);
    }

    /// An annotation's node: the whole annotation as the graph holds it,
    /// labelled by its motivation and typed by its tagging bodies.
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

    fn edge(&mut self, edge: KnowledgeGraphEdgesItem) {
        if edge.r#type == LINK {
            let ends = (edge.source.clone(), edge.target.clone());
            if edge.bidirectional == Some(true) {
                self.both_ways.insert(ends.clone());
            }
            self.linked.insert(ends);
        }
        self.edges.push(edge);
    }

    /// A link found beyond the first link out, which reaches `reached`, one
    /// of its two ends. It has no edge of its own where the graph has the
    /// link: from the one resource to the other, or the other way where that
    /// edge says it goes both ways. `bidirectional` is `None` where nothing
    /// said.
    fn link(
        &self,
        source: &ResourceId,
        target: &ResourceId,
        reached: &ResourceId,
        bidirectional: Option<bool>,
    ) -> Thing {
        let (from, to) = (source.to_string(), target.to_string());
        let had = self.linked.contains(&(from.clone(), to.clone()))
            || self.both_ways.contains(&(to, from));
        let own = (!had).then(|| edge(source.as_str(), target.as_str(), LINK, bidirectional));
        Thing {
            resource: reached.clone(),
            annotation: None,
            edges: own.into_iter().collect(),
            further: true,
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
        Err(Unsignalled::TimedOut) => {}
        Err(Unsignalled::Failed(said)) => return Err(Unbuilt::Wait(said)),
    }
    for pause in PAUSES {
        tokio::time::sleep(pause).await;
        if let Some(described) = graph.get_resource(resource_id).await? {
            return Ok(described);
        }
    }

    degraded.note(Projection::Graph);
    said::graph_behind(resource_id, recorded.last_sequence).write();
    Err(Unbuilt::Behind(resource_id.clone()))
}

/// What the node of a resource that cites another states: its name and its
/// types as the record describes it, and its id alone where it cannot be.
async fn cited_from(source: &ResourceId, record: &impl Record) -> Named {
    match described_if_readable(record, source).await {
        Some(recorded) => Named::of(&recorded.resource),
        None => Named {
            label: source.to_string(),
            types: Vec::new(),
        },
    }
}

/// The annotations that refer to a resource. A conversation that does is no
/// citation: a gather is the same whether or not one refers to what it is
/// around.
async fn annotations_referring_to(
    resource_id: &ResourceId,
    graph: &impl GraphReader,
) -> Result<Vec<Annotation>, GraphError> {
    let referring = graph.get_resource_referenced_by(resource_id, None).await?;
    let annotations = referring
        .into_iter()
        .filter_map(|reference| match reference {
            Reference::Annotation(annotation) => Some(*annotation),
            Reference::Conversation(_) => None,
        });
    Ok(annotations.collect())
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
            let link = built.link(at, &peer.id, &peer.id, Some(connection.bidirectional));
            built.take(link, ready(Named::of(peer))).await;
        }
        for annotation in annotations_referring_to(at, graph).await? {
            let source = target_source(&annotation.target);
            if source != at {
                let link = built.link(source, at, source, None);
                built.take(link, cited_from(source, record)).await;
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
    let referring = annotations_referring_to(resource_id, graph).await?;
    let on_it = graph.get_resource_annotations(resource_id).await?;

    let mut built = Built::around(&main);

    // Each connection has an edge of its own, whatever the graph has.
    for connection in connections {
        let peer = &connection.target_resource;
        let thing = Thing {
            resource: peer.id.clone(),
            annotation: None,
            edges: vec![edge(
                resource_id.as_str(),
                peer.id.as_str(),
                LINK,
                Some(connection.bidirectional),
            )],
            further: false,
        };
        built.take(thing, ready(Named::of(peer))).await;
    }

    // A citation is its linking annotation: a node, placed on its citing resource by `annotation-of` and pointed at
    // this resource by `cites`. An annotation on this resource is no citation of it.
    for annotation in referring {
        let source = target_source(&annotation.target).clone();
        if source == *resource_id {
            continue;
        }
        let id = annotation.id.as_str();
        let edges = vec![
            edge(id, source.as_str(), ANNOTATION_OF, None),
            edge(id, resource_id.as_str(), CITES, None),
        ];
        let thing = Thing {
            resource: source.clone(),
            annotation: Some(annotation),
            edges,
            further: false,
        };
        built.take(thing, cited_from(&source, record)).await;
    }

    for annotation in on_it {
        let own = edge(
            annotation.id.as_str(),
            resource_id.as_str(),
            ANNOTATION_OF,
            None,
        );
        let thing = Thing {
            resource: resource_id.clone(),
            annotation: Some(annotation),
            edges: vec![own],
            further: false,
        };
        built.take(thing, ready(Named::of(&main))).await;
    }

    let mut reached = 1;
    for _ in LEAST_DEPTH..depth {
        let frontier = built.resources[reached..].to_vec();
        reached = built.resources.len();
        one_link_further(&mut built, &frontier, graph, record).await?;
    }
    Ok(built.finished())
}
