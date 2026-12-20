"""The knowledge graph around one resource, built from the graph database and the record.

Both gathers build it (`protocol/contract/LIBRARIAN.md` § The knowledge graph).
The first node is the resource. Then each of its connections is a node and
an edge to it; then each annotation elsewhere that refers to it, with the
resource that annotation is on; then each annotation on it. A thing is a node
once, and keeps the name it was first given.

That is the graph one link out, and a depth of 1. A greater depth reaches
further, a link at a time and nearest first: each resource the last step
added is asked for what it links to and for what cites it, and each of those
is a resource node with a `link` edge between the two. Only the resource the
graph is built around has its annotations as nodes.

Each thing is taken whole or not at all, in that order. One there is no room
for is left out and the next is taken where there is room for it, and the
graph then says that it is `truncated`. The bounds are `MOST_NODES` and
`MOST_EDGES`, and `RESOURCE_CEILING` from the second link out on.

The graph database is written after the record, by the Weaver. A resource
the record holds and the graph database does not is waited for (§ The two
waits): for `weave:applied` to reach the sequence number of its last event,
then by asking the graph database again after longer and longer pauses. A
resource neither holds is unknown, and nothing waits. A resource the graph
database never comes to hold is the graph behind the views, and is not a
missing resource: it is counted, logged as a warning, and said in those
words. Only the resource the graph is built around is waited for.
"""

import asyncio
from collections.abc import Sequence
from dataclasses import dataclass
from typing import Final, final

from xynolog.annotations import entity_types, target_source
from xynolog.identifiers import ResourceId
from xynolog.model import stated
from xynolog.resources import resource_entity_types
from xynolog.types import (
    Annotation,
    GraphAnnotationNode,
    GraphResourceNode,
    KnowledgeGraph,
    KnowledgeGraphEdgesItem,
    KnowledgeGraphNodesItem,
    ResourceDescriptor,
)

from xynolog_librarian.bounds import most_items
from xynolog_librarian.grace import described_if_readable
from xynolog_librarian.log import LOG
from xynolog_librarian.reads import Degraded, GraphReads, Record, WeaveWaits, WeaveWaitTimedOut

__all__ = [
    "GRAPH_WAIT_BUDGET",
    "LARGEST_DEPTH",
    "LEAST_DEPTH",
    "MOST_EDGES",
    "MOST_NODES",
    "RESOURCE_CEILING",
    "DepthRefused",
    "GraphBehind",
    "ResourceUnknown",
    "build_knowledge_graph",
    "refuse_depth_out_of_bounds",
]

LEAST_DEPTH: Final = 1
"""The least depth a graph is built to: one link out from its resource."""

LARGEST_DEPTH: Final = 3
"""The greatest depth a graph is built to."""

MOST_NODES: Final = most_items(KnowledgeGraph, "nodes")
"""How many nodes a graph holds at most, resources and annotations together."""

MOST_EDGES: Final = most_items(KnowledgeGraph, "edges")
"""How many edges a graph holds at most."""

RESOURCE_CEILING: Final = 200
"""How many resource nodes a graph holds before a further link out adds no more."""

_SIGNAL_SECONDS: Final = 0.5
"""How long a build waits for `weave:applied` to reach the sequence number of a resource's last event."""

_PAUSES_SECONDS: Final = (0.025, 0.05, 0.1, 0.2)
"""The pause before each time the graph database is asked again, once the signal has come or its wait has run out."""

GRAPH_WAIT_BUDGET: Final[float] = _SIGNAL_SECONDS + sum(_PAUSES_SECONDS)
"""The longest a build waits for the graph, in seconds: the wait for the signal, and every pause after it."""

_LINK: Final = "link"
"""The type of an edge between two resources. A connection, as the graph package answers one, names no relationship type of its own."""

_ANNOTATION_OF: Final = "annotation-of"
"""The type of the edge from an annotation to the resource it is on."""


@final
class DepthRefused(Exception):
    """A graph's depth is less than `LEAST_DEPTH` or more than `LARGEST_DEPTH`: nothing is built."""


@final
class ResourceUnknown(Exception):
    """Neither the graph database nor the record holds the resource."""


@final
class GraphBehind(Exception):
    """The record holds the resource, and the graph database did not come to hold it within the wait. The resource is not missing."""


@final
@dataclass(frozen=True, slots=True)
class _Thing:
    """What the graph takes whole or not at all: the nodes it states, and the edges between them and what the graph has."""

    resource: ResourceId
    """The resource it reaches, which may be a node already."""
    described: ResourceDescriptor | None
    """The resource as the graph database described it, and `None` where only the record can."""
    annotation: Annotation | None
    edges: tuple[KnowledgeGraphEdgesItem, ...]
    further: bool
    """Whether it was found beyond the first link out."""


@final
class _Built:
    """A knowledge graph as it is built: a thing is a node once, and keeps the name it was first given.

    What bounds it is decided in `_has_room_for`, and nothing is added but by `take`.
    """

    def __init__(self, main: ResourceDescriptor, record: Record) -> None:
        """A graph that has the resource it is built around, and nothing else."""
        self._record: Final = record
        self._nodes: Final[list[KnowledgeGraphNodesItem]] = []
        self._edges: Final[list[KnowledgeGraphEdgesItem]] = []
        self.resources: Final[list[ResourceId]] = []
        """Each resource that is a node, in the order it became one."""
        self._truncated = False
        """Whether a bound kept anything out."""
        self._seen: Final[set[str]] = set()
        self._linked: Final[set[tuple[str, str]]] = set()
        self._both_ways: Final[set[tuple[str, str]]] = set()
        self._add_resource(main.id, main)

    def _has_room_for(self, thing: _Thing) -> bool:
        """Whether the graph may take a thing whole. A resource that is a node already takes no room."""
        adds_a_resource = thing.resource not in self._seen
        nodes = int(adds_a_resource) + int(thing.annotation is not None)
        if thing.further and adds_a_resource and len(self.resources) >= RESOURCE_CEILING:
            return False
        return len(self._nodes) + nodes <= MOST_NODES and len(self._edges) + len(thing.edges) <= MOST_EDGES

    async def take(self, thing: _Thing) -> None:
        """Take a thing whole: the resource it reaches, its annotation, and then its edges.

        One whose annotation is a node already is in the graph. One there is
        no room for is left out whole, and that is noted. The record is asked
        of its resource only once the thing is to be taken: the view of what
        is left out is not read.
        """
        if thing.annotation is not None and thing.annotation.id in self._seen:
            return
        if not self._has_room_for(thing):
            self._truncated = True
            return
        if thing.resource not in self._seen:
            described = await self._recorded(thing.resource) if thing.described is None else thing.described
            self._add_resource(thing.resource, described)
        if thing.annotation is not None:
            self._add_annotation(thing.annotation)
        for edge in thing.edges:
            self._add_edge(edge)

    async def _recorded(self, resource_id: ResourceId) -> ResourceDescriptor | None:
        """A resource as the record describes it, and `None` where it cannot be."""
        recorded = await described_if_readable(self._record, resource_id)
        return None if recorded is None else recorded.resource

    def _add_resource(self, resource_id: ResourceId, described: ResourceDescriptor | None) -> None:
        """A resource's node: named and typed by its description, and by its id alone where nobody described it."""
        label = resource_id if described is None else described.name
        types = [] if described is None else resource_entity_types(described)
        self._nodes.append(GraphResourceNode(id=resource_id, type="resource", label=label, entity_types=types))
        self._seen.add(resource_id)
        self.resources.append(resource_id)

    def _add_annotation(self, annotation: Annotation) -> None:
        """An annotation's node: the whole annotation, labelled by its motivation and typed by its tagging bodies."""
        self._nodes.append(
            GraphAnnotationNode(
                id=annotation.id,
                type="annotation",
                label=annotation.motivation,
                entity_types=entity_types(annotation),
                annotation=annotation,
            )
        )
        self._seen.add(annotation.id)

    def _add_edge(self, edge: KnowledgeGraphEdgesItem) -> None:
        self._edges.append(edge)
        if edge.type == _LINK:
            self._linked.add((edge.source, edge.target))
            if edge.bidirectional:
                self._both_ways.add((edge.source, edge.target))

    def has_link(self, source: ResourceId, target: ResourceId) -> bool:
        """Whether the graph has a link: an edge from the one resource to the other, or one the other way that says it goes both ways."""
        return (source, target) in self._linked or (target, source) in self._both_ways

    def finished(self) -> KnowledgeGraph:
        """The graph. `truncated` is said only where it is true."""
        return stated(KnowledgeGraph(nodes=self._nodes, edges=self._edges, truncated=True if self._truncated else None))


def refuse_depth_out_of_bounds(depth: int) -> None:
    """Refuse a graph's depth that is out of bounds. This is the one place that says what the bounds are, and in what words.

    Raises `DepthRefused` for a depth less than `LEAST_DEPTH` or more than
    `LARGEST_DEPTH`. A gather around a resource asks this before it reads
    anything.
    """
    if not LEAST_DEPTH <= depth <= LARGEST_DEPTH:
        raise DepthRefused(f"depth must be between {LEAST_DEPTH} and {LARGEST_DEPTH}")


async def _held(resource_id: ResourceId, graph: GraphReads, record: Record, weave: WeaveWaits, degraded: Degraded) -> ResourceDescriptor:
    """The resource's description, from the graph database, waited for where the record holds the resource and it does not yet."""
    described = await graph.get_resource(resource_id)
    if described is not None:
        return described
    recorded = await record.described(resource_id)
    if recorded is None:
        raise ResourceUnknown("Resource not found")

    # The signal first: it comes at the moment the Weaver has applied the resource's last event. A wait that fails in any
    # way but running out is raised, and is not asked past.
    try:
        await weave.when_applied(resource_id, recorded.last_sequence, _SIGNAL_SECONDS)
        described = await graph.get_resource(resource_id)
    except WeaveWaitTimedOut:
        described = None
    if described is not None:
        return described

    for pause in _PAUSES_SECONDS:
        await asyncio.sleep(pause)
        described = await graph.get_resource(resource_id)
        if described is not None:
            return described

    degraded.note("graph")
    LOG.warning(
        "Gather degraded: the graph did not come to hold a resource its view holds",
        extra={"resourceId": resource_id, "lastSequence": recorded.last_sequence, "waitedSeconds": GRAPH_WAIT_BUDGET},
    )
    raise GraphBehind(
        f"The graph is behind the views for {resource_id}: the views hold it and the graph does not "
        "(the Weaver has not applied it yet; the resource is not missing)"
    )


async def _one_link_further(built: _Built, frontier: Sequence[ResourceId], graph: GraphReads) -> None:
    """Take the graph one link further out from `frontier`, the resources its last step added.

    Each resource of the frontier is asked, in order, for what it links to
    and then for what cites it. Each answer is a resource node, and a `link`
    edge between the two unless the graph has that link. A resource that
    links to another is named and typed by the description the graph database
    answers with the connection; one that cites another as the record
    describes it. No annotation becomes a node.
    """
    for at in frontier:
        for connection in await graph.get_resource_connections(at):
            peer = connection.target_resource
            link = KnowledgeGraphEdgesItem(source=at, target=peer.id, type=_LINK, bidirectional=connection.bidirectional)
            edges = () if built.has_link(at, peer.id) else (link,)
            await built.take(_Thing(resource=peer.id, described=peer, annotation=None, edges=edges, further=True))
        for annotation in await graph.get_resource_referenced_by(at, None):
            source = target_source(annotation.target)
            if source == at:
                continue
            edges = () if built.has_link(source, at) else (KnowledgeGraphEdgesItem(source=source, target=at, type=_LINK),)
            await built.take(_Thing(resource=source, described=None, annotation=None, edges=edges, further=True))


async def build_knowledge_graph(
    resource_id: ResourceId, *, graph: GraphReads, record: Record, weave: WeaveWaits, degraded: Degraded, depth: int
) -> KnowledgeGraph:
    """The knowledge graph around a resource, `depth` links out: its nodes and its edges, in the order the page states.

    Raises `DepthRefused` for a depth out of bounds, before anything is
    read; `ResourceUnknown` where neither the graph database nor the record
    holds the resource; and `GraphBehind` where the record holds it and the
    graph database does not come to within `GRAPH_WAIT_BUDGET`. A read that
    fails is raised as it failed.
    """
    refuse_depth_out_of_bounds(depth)
    main = await _held(resource_id, graph, record, weave, degraded)
    connections = await graph.get_resource_connections(resource_id)
    referring = await graph.get_resource_referenced_by(resource_id, None)
    on_it = await graph.get_resource_annotations(resource_id)

    built = _Built(main, record)

    # Each connection has an edge of its own, whatever the graph has.
    for connection in connections:
        peer = connection.target_resource
        link = KnowledgeGraphEdgesItem(source=resource_id, target=peer.id, type=_LINK, bidirectional=connection.bidirectional)
        await built.take(_Thing(resource=peer.id, described=peer, annotation=None, edges=(link,), further=False))

    # A citation is its linking annotation: a node, placed on its citing resource by `annotation-of` and pointed at
    # this resource by `cites`. An annotation on this resource is no citation of it.
    for annotation in referring:
        source = target_source(annotation.target)
        if source == resource_id:
            continue
        placed = KnowledgeGraphEdgesItem(source=annotation.id, target=source, type=_ANNOTATION_OF)
        cites = KnowledgeGraphEdgesItem(source=annotation.id, target=resource_id, type="cites")
        await built.take(_Thing(resource=source, described=None, annotation=annotation, edges=(placed, cites), further=False))

    for annotation in on_it:
        placed = KnowledgeGraphEdgesItem(source=annotation.id, target=resource_id, type=_ANNOTATION_OF)
        await built.take(_Thing(resource=resource_id, described=main, annotation=annotation, edges=(placed,), further=False))

    # That is one link out. Each further link out starts from the resources the last one added, so the nearest come first.
    reached = 1
    for _ in range(LEAST_DEPTH, depth):
        frontier = built.resources[reached:]
        reached = len(built.resources)
        await _one_link_further(built, frontier, graph)

    return built.finished()
