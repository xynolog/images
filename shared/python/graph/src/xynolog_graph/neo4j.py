"""The neo4j reader: a graph in a Neo4j database, asked in Cypher through Neo4j's own client.

What it leans on in the client (`neo4j`, the extra of the same name): the
asynchronous driver, and `execute_query`, which runs a statement that stands
alone.

The graph it reads is the one the Weaver keeps, in the shape Protocol states
(`protocol/specs/src/graph/schema.json`):

- a resource is a node `(:Resource)` whose properties are exactly the codec's
  (`xynolog_graph.codec.ResourceProperties`), its entity types as a list;
- an annotation is a node `(:Annotation)` whose properties are exactly the
  codec's; an edge `-[:BELONGS_TO]->` to the resource it is on; an edge
  `-[:REFERENCES]->` to the resource it links to; and an edge
  `-[:TAGGED_AS]->` to an `(:EntityType {name})` for each entity tag;
- a link's target the graph has not been given yet is a **stub**: a
  `(:Resource)` with its id and `stub: true` and nothing else. It is not a
  resource the graph has: it is never read, listed, counted or followed.

It makes nothing in the database: no constraint, no index, no node, no edge,
no property. The Weaver makes the schema, and until it has, a read is slower
and no different.
"""

from collections.abc import Sequence
from typing import TYPE_CHECKING, Final, LiteralString, final, override
from urllib.parse import urlsplit

from pydantic import TypeAdapter
from xynolog.identifiers import ResourceId
from xynolog.types import Annotation, Motivation, Neo4jUri, ResourceDescriptor

from xynolog_graph._query import search_terms
from xynolog_graph.codec import LINKING, decode_annotation, decode_resource
from xynolog_graph.interface import (
    EntityTypeCount,
    GraphConnection,
    GraphReader,
    ResourceListing,
    ResourceQuery,
)

try:
    from neo4j import AsyncDriver, AsyncGraphDatabase, Record
except ModuleNotFoundError as missing:
    if missing.name != "neo4j":
        raise
    raise ModuleNotFoundError(
        "The neo4j reader needs Neo4j's `neo4j` client, which is not installed. It comes with the extra: install `xynolog-graph[neo4j]`.",
        name=missing.name,
    ) from missing

if TYPE_CHECKING:
    from neo4j.graph import Node

__all__ = ["Neo4jGraphReader"]

_NAMES: Final = TypeAdapter[list[str]](list[str])
_COUNT: Final = TypeAdapter[int](int)
_TEXT: Final = TypeAdapter[str](str)

# An annotation with its entity tags, however it was matched as `a`.
_WITH_TAGS: Final[LiteralString] = "OPTIONAL MATCH (a)-[:TAGGED_AS]->(et:EntityType) RETURN a, collect(et.name) AS tags"

# A stub is a link's target the graph has not been given yet. It is not a resource the graph has.
_HELD: Final[LiteralString] = "coalesce(d.stub, false) = false"


def _resource(node: "Node") -> ResourceDescriptor:
    """The resource a node is. Which properties a resource has, and which it must have, is the codec's."""
    return decode_resource(dict(node))


def _annotation(node: "Node", tags: object) -> Annotation:
    """The annotation a node and the names of its tag edges are.

    The codec reads text. A row written by something else can hold one of
    Neo4j's own temporal values, which the client hands back as an object:
    it is put into text here, before the codec sees it.
    """
    properties = {name: value if isinstance(value, str) else str(value) for name, value in dict(node).items() if value is not None}
    return decode_annotation(properties, _NAMES.validate_python(tags))


def _annotations(records: Sequence[Record]) -> list[Annotation]:
    return [_annotation(record["a"], record["tags"]) for record in records]


@final
class Neo4jGraphReader(GraphReader):
    """A graph in a Neo4j database, as a service that only reads it asks it. See the module's documentation.

    `uri` is where the database is reached over Bolt (`bolt://host:7687`),
    `username` and `password` who asks, and `database` which of the server's
    databases holds the graph. Every one is stated. A `uri` at the server's
    Query API (`http://` or `https://`) is refused, naming it: Neo4j's client
    speaks Bolt only.

    Connecting asks the database for an answer, which changes nothing, and
    raises where the database cannot be reached. A read of a database
    nothing has written to answers nothing: no resource, no annotation, no
    count.
    """

    def __init__(self, *, uri: Neo4jUri, username: str, password: str, database: str) -> None:
        # Neo4j's client speaks Bolt. An address at the server's Query API is refused when the service starts, and not
        # at its first read. So is one the client itself refuses, which it does by repeating all that was written: a
        # password may be there. A refusal names the member, `graph.uri`, and never any part of what it holds.
        if uri.startswith(("http://", "https://")):
            raise ValueError("graph.uri is the Query API's, over HTTP: this reader speaks Bolt only, at bolt:// or bolt+s://")
        try:
            address = urlsplit(uri)
            _ = address.port  # reading it is what refuses one that is no number, by repeating it
        except ValueError:
            raise ValueError("graph.uri is no address of a server") from None
        if address.username or address.password:
            raise ValueError(
                "graph.uri holds a user or a password, where the configuration names the user and the environment holds the password"
            )
        if address.query:
            raise ValueError("graph.uri has a query, where a Neo4j is named by its scheme, its host and its port alone")
        self._uri: Final = uri
        self._username: Final = username
        self._password: Final = password
        self._database: Final = database
        self._driver: AsyncDriver | None = None

    @override
    async def connect(self) -> None:
        driver = AsyncGraphDatabase.driver(
            self._uri, auth=(self._username, self._password), max_connection_pool_size=50, connection_acquisition_timeout=60.0
        )
        try:
            # The driver dials when it is first asked, so this is what reaches the database. It changes nothing there.
            await driver.execute_query("RETURN 1", database_=self._database)
        except BaseException:
            await driver.close()
            raise
        self._driver = driver

    @override
    async def disconnect(self) -> None:
        driver, self._driver = self._driver, None
        if driver is not None:
            await driver.close()

    def _reached(self) -> AsyncDriver:
        if self._driver is None:
            raise RuntimeError("the neo4j graph is not connected: `connect` it")
        return self._driver

    async def _ask(self, statement: LiteralString, **parameters: object) -> list[Record]:
        """One statement, in a transaction of its own, and every record it answers."""
        answered = await self._reached().execute_query(statement, parameters_=parameters, database_=self._database)
        return answered.records

    # ── Resources ──────────────────────────────────────────────────────

    @override
    async def get_resource(self, resource_id: ResourceId) -> ResourceDescriptor | None:
        records = await self._ask("MATCH (d:Resource {id: $id}) WHERE " + _HELD + " RETURN d", id=resource_id)
        return _resource(records[0]["d"]) if records else None

    @override
    async def list_resources(self, query: ResourceQuery) -> ResourceListing:
        terms = search_terms(query.search) if query.search else []
        parameters: dict[str, object] = {
            "archived": query.archived,
            "entityTypes": list(query.entity_types),
            "terms": terms,
            "search": (query.search or "").strip().lower(),
            "skip": query.offset,
            "limit": query.limit,
        }
        # Every word must appear, each in the name, the storage location or an entity type.
        matched: LiteralString = (
            "MATCH (d:Resource) WHERE " + _HELD + " "
            "AND ($archived IS NULL OR d.archived = $archived) "
            "AND (size($entityTypes) = 0 OR ANY(wanted IN $entityTypes WHERE wanted IN d.entityTypes)) "
            "AND ALL(term IN $terms WHERE toLower(d.name) CONTAINS term "
            "OR toLower(coalesce(d.storageUri, '')) CONTAINS term "
            "OR ANY(held IN coalesce(d.entityTypes, []) WHERE toLower(held) CONTAINS term)) "
        )
        (counted,) = await self._ask(matched + "RETURN count(d) AS total", **parameters)
        # Ranked here and not over the page returned, which would order one page and not the matches. With no
        # search every resource has the one rank.
        records = await self._ask(
            matched + "WITH d, CASE "
            "WHEN size($terms) = 0 THEN 0 "
            "WHEN toLower(d.name) = $search THEN 0 "
            "WHEN toLower(d.name) STARTS WITH $search THEN 1 "
            "WHEN ALL(term IN $terms WHERE toLower(d.name) CONTAINS term) THEN 2 "
            "ELSE 3 END AS rank "
            "RETURN d ORDER BY rank, d.created DESC, d.id SKIP $skip LIMIT $limit",
            **parameters,
        )
        return ResourceListing(resources=[_resource(record["d"]) for record in records], total=_COUNT.validate_python(counted["total"]))

    # ── What is linked to what ─────────────────────────────────────────

    @override
    async def get_resource_annotations(self, resource_id: ResourceId) -> list[Annotation]:
        return _annotations(
            await self._ask("MATCH (a:Annotation {resourceId: $id}) " + _WITH_TAGS + " ORDER BY a.created DESC, a.id", id=resource_id)
        )

    @override
    async def get_resource_referenced_by(self, resource_id: ResourceId, motivation: Motivation | None) -> list[Annotation]:
        return _annotations(
            await self._ask(
                "MATCH (a:Annotation)-[:REFERENCES]->(:Resource {id: $id}) WHERE $motivation IS NULL OR a.motivation = $motivation "
                + _WITH_TAGS
                + " ORDER BY a.created DESC, a.id",
                id=resource_id,
                motivation=motivation,
            )
        )

    async def _by_id(self, annotation_ids: Sequence[str]) -> dict[str, Annotation]:
        """The annotations of those ids that the graph holds, each by its id."""
        records = await self._ask("MATCH (a:Annotation) WHERE a.id IN $ids " + _WITH_TAGS, ids=list(annotation_ids))
        return {str(annotation.id): annotation for annotation in _annotations(records)}

    @override
    async def get_resource_connections(self, resource_id: ResourceId) -> list[GraphConnection]:
        records = await self._ask(
            "MATCH (:Resource {id: $id})<-[:BELONGS_TO]-(a:Annotation {motivation: $linking})-[:REFERENCES]->(d:Resource) "
            "WHERE " + _HELD + " "
            "WITH d, a ORDER BY a.created DESC, a.id "
            "WITH d, collect(a.id) AS links "
            "RETURN d, links, "
            "EXISTS { (d)<-[:BELONGS_TO]-(:Annotation {motivation: $linking})-[:REFERENCES]->(:Resource {id: $id}) } AS back "
            "ORDER BY d.id",
            id=resource_id,
            linking=LINKING,
        )
        linking = [(record, _NAMES.validate_python(record["links"])) for record in records]
        held = await self._by_id([link for _, links in linking for link in links])
        return [
            GraphConnection(
                target_resource=_resource(record["d"]), annotations=[held[link] for link in links], bidirectional=bool(record["back"])
            )
            for record, links in linking
        ]

    # ── What the graph holds, counted ──────────────────────────────────

    @override
    async def get_entity_type_stats(self) -> list[EntityTypeCount]:
        records = await self._ask(
            "MATCH (d:Resource) WHERE " + _HELD + " UNWIND d.entityTypes AS type RETURN type, count(*) AS count ORDER BY count DESC, type"
        )
        return [
            EntityTypeCount(type=_TEXT.validate_python(record["type"]), count=_COUNT.validate_python(record["count"])) for record in records
        ]
