"""The neo4j reader, held against a real neo4j whose graph this module puts there itself, in the shape Protocol states.

Not collected with the package's tests, which need no database: run as
`uv run pytest tests/neo4j_live.py`, told where a neo4j is by `NEO4J_HOST`
and with which password by `NEO4J_PASSWORD`. A run without them fails and
says why. It is not skipped: a reader nothing ran against a database is a
reader nothing is known of.

Everything the database holds is deleted before each case. Point it at no
database that holds anything to keep.

The Weaver writes the graph, in Rust. So the graph a reader is asked of here
is put in the neo4j by this module's own statements. Each case of Protocol's
graph store table states a history of writes and what is read after it. The
graph a history leaves is the one the store in memory, held to the same
table, has at its end. It is put in the neo4j as
`protocol/specs/src/graph/schema.json` states a graph: each node under its
kind's label, holding its codec's row; each relationship of its type, between
the kinds of node it joins; and a stub where a link leads to a resource the
graph does not hold. What the reader then answers is what the table says. An
annotation the table reads by its id, which a reader has no read for, is read
among those on its resource.

The rest is what only a database shows of a reader: that connecting it makes
no constraint and no index, by the ones the database then says it has; and
that a read of a database that holds nothing, and has no schema, answers
nothing and makes nothing.
"""

import os
import sys
from collections.abc import Mapping
from typing import Final, LiteralString

import pytest
from aio import run
from neo4j import AsyncGraphDatabase
from pydantic import JsonValue, TypeAdapter
from spec import text
from store_cases import CASES, make_read, make_write
from xynolog.annotations import body_source, entity_types, target_source
from xynolog.identifiers import ResourceId
from xynolog.model import written
from xynolog.protocol_data import GraphStoreCasesAnnotationRead, GraphStoreCasesCasesItem
from xynolog.service_tables import GRAPH_SCHEMA
from xynolog.types import GraphSchemaRelationshipsBelongsTo, Neo4jUri

from xynolog_graph.codec import encode_annotation, encode_resource
from xynolog_graph.interface import ResourceQuery
from xynolog_graph.memory import MemoryGraphDatabase
from xynolog_graph.neo4j import Neo4jGraphReader

NODES: Final = GRAPH_SCHEMA.nodes
KINDS: Final = {"resource": NODES.resource, "annotation": NODES.annotation, "entityType": NODES.entity_type}
"""Each kind of node, by the name a relationship and the stub give it."""

_ROWS: Final = TypeAdapter[list[dict[str, JsonValue]]](list[dict[str, JsonValue]])


def told() -> tuple[str, str]:
    """Where the neo4j is, and its password. A run that was not told fails here, and says why."""
    host, password = os.environ.get("NEO4J_HOST"), os.environ.get("NEO4J_PASSWORD")
    assert host, "NEO4J_HOST is not set: these cases run against a real neo4j, and are told where it is"
    assert password, "NEO4J_PASSWORD is not set: these cases run against a real neo4j, and are told its password"
    return host, password


def reader() -> Neo4jGraphReader:
    """A reader of the neo4j, not yet connected."""
    host, password = told()
    return Neo4jGraphReader(uri=Neo4jUri(f"bolt://{host}:7687"), username="neo4j", password=password, database="neo4j")


async def rows(statement: LiteralString, **parameters: object) -> list[dict[str, JsonValue]]:
    """What the database itself answers a statement with, asked with no part of the reader."""
    host, password = told()
    async with AsyncGraphDatabase.driver(f"bolt://{host}:7687", auth=("neo4j", password)) as driver:
        answered = await driver.execute_query(statement, parameters_=parameters, database_="neo4j")
        return _ROWS.validate_python([record.data() for record in answered.records])


# ── The graph the Weaver keeps ─────────────────────────────────────────


async def put_node(kind: str, properties: Mapping[str, object]) -> None:
    """A node of a kind, holding those properties and no more."""
    await rows("CREATE (n:$($label)) SET n = $properties", label=KINDS[kind].label, properties=dict(properties))


async def put_relationship(stated: GraphSchemaRelationshipsBelongsTo, start: str, end: str) -> None:
    """A relationship of a stated type, from the node of its one kind whose key is `start` to the node of its other whose key is `end`."""
    from_, to = KINDS[stated.from_], KINDS[stated.to]
    (made,) = await rows(
        "MATCH (a:$($from)) WHERE a[$fromKey] = $start MATCH (b:$($to)) WHERE b[$toKey] = $end "
        "CREATE (a)-[made:$($type)]->(b) RETURN count(made) AS made",
        type=stated.type,
        start=start,
        end=end,
        fromKey=from_.key,
        toKey=to.key,
        **{"from": from_.label, "to": to.label},
    )
    assert made == {"made": 1}, f"{start} and {end} are not one node each"


async def put(held: MemoryGraphDatabase) -> None:
    """Put the graph a store in memory holds in the neo4j, as the schema states one."""
    resources = (await held.list_resources(ResourceQuery(limit=sys.maxsize))).resources
    annotations = [each for resource in resources for each in await held.get_resource_annotations(resource.id)]
    links = {annotation.id: body_source(annotation.body) for annotation in annotations}
    for resource in resources:
        await put_node("resource", encode_resource(resource))
    stub = GRAPH_SCHEMA.stub
    for target in sorted({linked for linked in links.values() if linked is not None} - {resource.id for resource in resources}):
        await put_node(stub.node, {KINDS[stub.node].key: target, stub.marker: True})
    for tag in sorted({tag for annotation in annotations for tag in entity_types(annotation)}):
        await put_node("entityType", {NODES.entity_type.key: tag})
    joins = GRAPH_SCHEMA.relationships
    for annotation in annotations:
        await put_node("annotation", encode_annotation(annotation))
        await put_relationship(joins.belongs_to, annotation.id, target_source(annotation.target))
        linked = links[annotation.id]
        if linked is not None:
            await put_relationship(joins.references, annotation.id, linked)
        for tag in entity_types(annotation):
            await put_relationship(joins.tagged_as, annotation.id, tag)


async def emptied() -> None:
    """Leave the database holding nothing and with no schema: as it is before a Weaver has connected to it."""
    await rows("MATCH (n) DETACH DELETE n")
    await rows("DROP CONSTRAINT made_here IF EXISTS")
    await rows("DROP INDEX asked_for_here IF EXISTS")
    assert await schema() == ([], [])


async def read_among_those_on_each_resource(reading: Neo4jGraphReader, read: GraphStoreCasesAnnotationRead) -> None:
    """An annotation the table reads by its id. A reader has no such read: it answers the annotation, whole, among those on its resource."""
    resources = (await reading.list_resources(ResourceQuery(limit=sys.maxsize))).resources
    answered = [each for resource in resources for each in await reading.get_resource_annotations(resource.id)]
    assert [written(each) for each in answered if each.id == read.annotation_id] == ([] if read.answers is None else [read.answers])


@pytest.mark.parametrize("case", [pytest.param(case, id=case.why) for case in CASES])
def test_the_reader_answers_as_the_table_says_of_the_graph_each_history_leaves(case: GraphStoreCasesCasesItem) -> None:
    async def whole() -> None:
        held = MemoryGraphDatabase()
        for write in case.writes:
            await make_write(held, write)
        await emptied()
        await put(held)
        reading = reader()
        await reading.connect()
        try:
            for read in case.reads:
                if isinstance(read, GraphStoreCasesAnnotationRead):
                    await read_among_those_on_each_resource(reading, read)
                else:
                    await make_read(reading, read)
        finally:
            await reading.disconnect()

    run(whole())


# ── What a reader makes ────────────────────────────────────────────────


async def schema() -> tuple[list[str], list[str]]:
    """The name of every constraint the database itself says it has, and of every index somebody asked for.

    Two kinds of index nobody asked for are left out: the ones neo4j keeps
    of its labels and its relationship types from the start, and the one it
    keeps for each constraint, which comes and goes with that constraint.
    """
    constraints = await rows("SHOW CONSTRAINTS YIELD name RETURN name")
    indexes = await rows("SHOW INDEXES YIELD name, type, owningConstraint WHERE type <> 'LOOKUP' AND owningConstraint IS NULL RETURN name")
    return sorted(text(row["name"], "name") for row in constraints), sorted(text(row["name"], "name") for row in indexes)


def test_a_reader_that_connects_makes_no_constraint_and_no_index() -> None:
    async def whole() -> None:
        await emptied()
        reading = reader()
        await reading.connect()
        try:
            assert await schema() == ([], [])
        finally:
            await reading.disconnect()
        # The other half: the same question finds one of each once it is made.
        await rows("CREATE CONSTRAINT made_here FOR (n:MadeHere) REQUIRE n.id IS UNIQUE")
        await rows("CREATE INDEX asked_for_here FOR (n:MadeHere) ON (n.name)")
        assert await schema() == (["made_here"], ["asked_for_here"])
        await emptied()

    run(whole())


def test_a_read_of_a_database_that_holds_nothing_answers_nothing_and_makes_nothing() -> None:
    async def whole() -> None:
        await emptied()
        nowhere = ResourceId("nowhere")
        reading = reader()
        await reading.connect()
        try:
            assert await reading.get_resource(nowhere) is None
            listing = await reading.list_resources(ResourceQuery(search="some words", entity_types=["Person"], archived=False))
            assert (listing.resources, listing.total) == ([], 0)
            assert await reading.get_resource_annotations(nowhere) == []
            assert await reading.get_resource_referenced_by(nowhere, None) == []
            assert await reading.get_resource_referenced_by(nowhere, "linking") == []
            assert await reading.get_resource_connections(nowhere) == []
            assert await reading.get_entity_type_stats() == []
            assert await schema() == ([], [])
            assert await rows("MATCH (n) RETURN count(n) AS held") == [{"held": 0}]
        finally:
            await reading.disconnect()

    run(whole())
