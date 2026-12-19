"""The janusgraph reader has never run against a server.

It asks JanusGraph's Gremlin server through Apache TinkerPop's client
(`gremlinpython`, the extra `janusgraph`). What it leans on in that client
is `xynolog_graph._gremlin`'s to say. The client is synchronous and runs an
event loop of its own, so the reader never asks it on its loop: each call is
run on a thread (`asyncio.to_thread`), on the client's one connection, one
at a time and in the order asked. That is at one place, `_in_turn`.

A traversal is Gremlin script text. A value is never part of the text: it is
bound, under a name the script has.

What it reads:

- a resource is a vertex `Resource` whose properties are the codec's
  (`xynolog_graph.codec.ResourceProperties`), its entity types as a JSON
  string;
- an annotation is a vertex `Annotation` whose properties are exactly the
  codec's, with an edge `TAGGED_AS` to an `EntityType` vertex, by its
  `name`, for each entity tag.

**It does not read the graph the Weaver keeps in a JanusGraph.** The Weaver
keeps a vertex's id as `identifier`, where this asks for `id`, and asks its
server over HTTP, where this opens a WebSocket.

Nor is it everywhere what `xynolog_graph.interface` says of a reader:

- no entity tag is read: `has('EntityType')` asks for a property of that
  name, and no vertex has one;
- annotations are answered in the order the server gives them, and those
  that link to a resource whatever motivation is asked for; a connection
  holds every annotation that is not a highlight and is never bidirectional;
  and entity types are counted in no order.
"""

import asyncio
from collections.abc import Callable, Iterable, Sequence
from typing import Final, final, override

from pydantic import JsonValue, TypeAdapter
from xynolog.annotations import body_source
from xynolog.identifiers import ResourceId
from xynolog.model import json_value
from xynolog.types import Annotation, Motivation, ResourceDescriptor

from xynolog_graph._gremlin import GremlinClient, answered, gremlin_client
from xynolog_graph._query import query_resources
from xynolog_graph.codec import LINKING, decode_annotation, decode_resource, stored_annotation_type
from xynolog_graph.interface import (
    EntityTypeCount,
    GraphConnection,
    GraphReader,
    ResourceListing,
    ResourceQuery,
)

__all__ = ["JanusGraphReader"]

_open_client: Final = gremlin_client("janusgraph")

type _Vertex = dict[str, list[JsonValue]]
"""A vertex's properties as `valueMap()` answers them: each a list of its values."""

_VERTICES: Final = TypeAdapter[list[_Vertex]](list[_Vertex])
_NAMES: Final = TypeAdapter[list[str]](list[str])

# A resource and an annotation, each by its id, however a traversal goes on from it.
_RESOURCE: Final = "g.V().has('Resource', 'id', rid)"
_ANNOTATION: Final = "g.V().has('Annotation', 'id', aid)"


def _first(vertex: _Vertex) -> dict[str, JsonValue]:
    """A vertex's properties, each as its one value. A property that holds nothing is left out."""
    return {name: values[0] for name, values in vertex.items() if values and values[0] is not None}


def _resource(vertex: _Vertex) -> ResourceDescriptor:
    """The resource a vertex is.

    A list is kept as a JSON string, and a server hands a boolean
    back as itself or as text. What the properties mean, and which a
    resource must have, is the codec's.
    """
    properties: dict[str, object] = {**_first(vertex)}
    held = properties.get("entityTypes")
    if isinstance(held, str):
        properties["entityTypes"] = json_value(held)
    if "archived" in properties:
        archived = properties["archived"]
        properties["archived"] = archived is True or archived == "true"
    return decode_resource(properties)


def _annotation(vertex: _Vertex, tags: Iterable[str]) -> Annotation:
    """The annotation a vertex and the names of its tag edges are. The codec reads text: a property that is not text is put into it here."""
    properties = {name: value if isinstance(value, str) else str(value) for name, value in _first(vertex).items()}
    return decode_annotation(properties, tags)


def _by_entity_type(resources: Iterable[ResourceDescriptor]) -> dict[str, int]:
    """How many of those resources have each entity type, in the order each type is first met."""
    counts: dict[str, int] = {}
    for resource in resources:
        for entity_type in resource.entity_types or ():
            counts[entity_type] = counts.get(entity_type, 0) + 1
    return counts


@final
class JanusGraphReader(GraphReader):
    """A graph in a JanusGraph database. See the module's documentation.

    `host` and `port` are where JanusGraph's Gremlin server is reached, over
    a WebSocket. Both are stated.
    """

    def __init__(self, *, host: str, port: int) -> None:
        self._host: Final = host
        self._port: Final = port
        self._client: GremlinClient | None = None
        self._turn: Final = asyncio.Lock()

    async def _in_turn[**P, T](self, call: Callable[P, T], *arguments: P.args, **named: P.kwargs) -> T:
        """Run one call of the client off the loop: on a thread, after every call asked before it."""
        async with self._turn:
            return await asyncio.to_thread(call, *arguments, **named)

    @override
    async def connect(self) -> None:
        client = _open_client(f"ws://{self._host}:{self._port}/gremlin")
        try:
            # The client connects when it is first asked, so this is what reaches the server.
            await self._in_turn(answered, client, "g.V().limit(1)", {})
        except BaseException:
            await self._in_turn(client.close)
            raise
        self._client = client

    @override
    async def disconnect(self) -> None:
        client, self._client = self._client, None
        if client is not None:
            await self._in_turn(client.close)

    def _reached(self) -> GremlinClient:
        if self._client is None:
            raise RuntimeError("the janusgraph reader is not connected: `connect` it")
        return self._client

    async def _ask(self, script: str, **bindings: object) -> list[object]:
        """One traversal, and every result it answers."""
        return await self._in_turn(answered, self._reached(), script, bindings)

    async def _vertices(self, script: str, **bindings: object) -> list[_Vertex]:
        """A traversal that ends in `valueMap()`: the properties of each vertex it reaches."""
        return _VERTICES.validate_python(await self._ask(script, **bindings))

    # ── Resources ──────────────────────────────────────────────────────

    @override
    async def get_resource(self, resource_id: ResourceId) -> ResourceDescriptor | None:
        vertices = await self._vertices(_RESOURCE + ".valueMap()", rid=resource_id)
        return _resource(vertices[0]) if vertices else None

    async def _resources(self) -> list[ResourceDescriptor]:
        """Every resource the graph holds."""
        return [_resource(vertex) for vertex in await self._vertices("g.V().hasLabel('Resource').valueMap()")]

    @override
    async def list_resources(self, query: ResourceQuery) -> ResourceListing:
        # Filtered, ranked and paged here and not by the server, with what the in-memory store answers a listing from.
        return query_resources(await self._resources(), query)

    # ── Annotations ────────────────────────────────────────────────────

    async def _tags(self, annotation_id: object) -> list[str]:
        """The names an annotation's tag edges lead to."""
        names = _NAMES.validate_python(
            await self._ask(_ANNOTATION + ".out('TAGGED_AS').has('EntityType').values('name')", aid=annotation_id)
        )
        return [name for name in names if name]

    async def _with_tags(self, vertices: Sequence[_Vertex]) -> list[Annotation]:
        """The annotation each of those vertices is, with its tags: one traversal more for each."""
        return [_annotation(vertex, await self._tags(_first(vertex).get("id"))) for vertex in vertices]

    # ── What is linked to what ─────────────────────────────────────────

    async def _list_annotations(self, resource_id: ResourceId, stored_type: str | None) -> list[Annotation]:
        """The annotations on a resource: all of them, or those stored with one `type`."""
        on = "g.V().hasLabel('Annotation').has('resourceId', rid)"
        if stored_type is None:
            return await self._with_tags(await self._vertices(on + ".valueMap()", rid=resource_id))
        return await self._with_tags(await self._vertices(on + ".has('type', stored).valueMap()", rid=resource_id, stored=stored_type))

    @override
    async def get_resource_annotations(self, resource_id: ResourceId) -> list[Annotation]:
        return await self._list_annotations(resource_id, None)

    @override
    async def get_resource_referenced_by(self, resource_id: ResourceId, motivation: Motivation | None) -> list[Annotation]:
        del motivation
        return await self._with_tags(await self._vertices("g.V().hasLabel('Annotation').has('source', rid).valueMap()", rid=resource_id))

    @override
    async def get_resource_connections(self, resource_id: ResourceId) -> list[GraphConnection]:
        targets: dict[str, ResourceDescriptor] = {}
        links: dict[str, list[Annotation]] = {}
        # Asked for by the `type` a reference is stored with, which is the one the codec derives from its motivation.
        for reference in await self._list_annotations(resource_id, stored_annotation_type(LINKING)):
            linked = body_source(reference.body)
            if linked is None:
                continue
            target = await self.get_resource(linked)
            if target is not None:
                targets[target.id] = target
                links.setdefault(target.id, []).append(reference)
        return [
            GraphConnection(target_resource=targets[linked], annotations=annotations, bidirectional=False)
            for linked, annotations in links.items()
        ]

    # ── What the graph holds, counted ──────────────────────────────────

    @override
    async def get_entity_type_stats(self) -> list[EntityTypeCount]:
        return [EntityTypeCount(type=entity_type, count=count) for entity_type, count in _by_entity_type(await self._resources()).items()]
