"""What every store answers after a history of writes: Protocol's `graph/store-cases.json`, run against a store.

The table is read by the SDK's loader (`xynolog.protocol_data.graph_store_cases`)
from the Protocol checkout. Each case runs on a store that holds nothing: its
writes in order, then its reads. A write the case says is refused must be
refused, by a refusal that names the word the case states, and one that is not
answers the resource or the annotation as the store then holds it: what the
store reads of it next. Each read is made by the store, and then by each
reader the test module names. A reader makes every read but `annotationRead`,
which is the store's alone.

`test_memory.py` runs it against the in-memory store, and `neo4j_live.py`
against a real neo4j, with the neo4j reader.
"""

from collections.abc import Awaitable
from typing import Final, assert_never

import pytest
from aio import run
from contract import GraphContract
from spec import ROOT
from xynolog.identifiers import AnnotationId, ResourceId
from xynolog.model import written
from xynolog.protocol_data import (
    GraphStoreCasesAnnotationDeleted,
    GraphStoreCasesAnnotationRead,
    GraphStoreCasesAnnotationsOfResource,
    GraphStoreCasesAnnotationStored,
    GraphStoreCasesAnnotationUpdated,
    GraphStoreCasesCasesItem,
    GraphStoreCasesCleared,
    GraphStoreCasesConnections,
    GraphStoreCasesEntityTypesCounted,
    GraphStoreCasesReferencedBy,
    GraphStoreCasesResourceChanged,
    GraphStoreCasesResourceDeleted,
    GraphStoreCasesResourceRead,
    GraphStoreCasesResourcesListed,
    GraphStoreCasesResourceStored,
    GraphStoreCasesWritesItem,
    graph_store_cases,
)
from xynolog.types import Annotation, ResourceDescriptor

from xynolog_graph.interface import GraphDatabase, GraphReader, ResourceChange, ResourceQuery

CASES: Final = graph_store_cases(ROOT / "protocol").cases

_REFUSALS: Final = (ValueError, LookupError)
"""How a store refuses a write: what the codec refuses is a `ValueError`, and what the graph does not hold a `LookupError`."""


async def _refused(refusal: str, attempt: Awaitable[object]) -> None:
    """`attempt` is refused, by a refusal that names `refusal`. It changes nothing, which the case's reads hold."""
    with pytest.raises(_REFUSALS) as raised:
        await attempt
    assert refusal in str(raised.value)


async def _write(store: GraphDatabase, write: GraphStoreCasesWritesItem) -> None:
    """One write of a history. What it answers is what the store then reads of what it wrote."""
    match write:
        case GraphStoreCasesResourceStored():
            resource = ResourceDescriptor.model_validate(write.resource)
            if write.refused is not None:
                await _refused(write.refused, store.create_resource(resource))
            else:
                assert await store.create_resource(resource) == await store.get_resource(resource.id)
        case GraphStoreCasesResourceChanged():
            resource_id = ResourceId(write.resource_id)
            change = ResourceChange(archived=write.archived, entity_types=write.entity_types)
            if write.refused is not None:
                await _refused(write.refused, store.update_resource(resource_id, change))
            else:
                assert await store.update_resource(resource_id, change) == await store.get_resource(resource_id)
        case GraphStoreCasesResourceDeleted():
            await store.delete_resource(ResourceId(write.resource_id))
        case GraphStoreCasesAnnotationStored():
            annotation = Annotation.model_validate(write.annotation)
            if write.refused is not None:
                await _refused(write.refused, store.create_annotation(annotation))
            else:
                assert await store.create_annotation(annotation) == await store.get_annotation(annotation.id)
        case GraphStoreCasesAnnotationUpdated():
            annotation_id = AnnotationId(write.annotation_id)
            updates = written(write.updates)
            if write.refused is not None:
                await _refused(write.refused, store.update_annotation(annotation_id, updates))
            else:
                assert await store.update_annotation(annotation_id, updates) == await store.get_annotation(annotation_id)
        case GraphStoreCasesAnnotationDeleted():
            await store.delete_annotation(AnnotationId(write.annotation_id))
        case GraphStoreCasesCleared():
            await store.clear_database()
        case _:
            assert_never(write)


type _ReadOfAReader = (
    GraphStoreCasesResourceRead
    | GraphStoreCasesResourcesListed
    | GraphStoreCasesAnnotationsOfResource
    | GraphStoreCasesReferencedBy
    | GraphStoreCasesConnections
    | GraphStoreCasesEntityTypesCounted
)
"""Every read but `annotationRead`: what a reader makes, as a store does."""


async def _read(reader: GraphReader, read: _ReadOfAReader) -> None:
    """One read of a history, made by a reader of the graph, which a store is too: it answers what the case says."""
    match read:
        case GraphStoreCasesResourceRead():
            held = await reader.get_resource(ResourceId(read.resource_id))
            assert (None if held is None else written(held)) == read.answers
        case GraphStoreCasesResourcesListed():
            query = ResourceQuery(
                entity_types=read.entity_types, search=read.search, archived=read.archived, offset=read.offset, limit=read.limit
            )
            listing = await reader.list_resources(query)
            assert ([str(each.id) for each in listing.resources], listing.total) == (read.answers.resources, read.answers.total)
        case GraphStoreCasesAnnotationsOfResource():
            on_it = await reader.get_resource_annotations(ResourceId(read.resource_id))
            assert [str(each.id) for each in on_it] == read.answers
        case GraphStoreCasesReferencedBy():
            linking = await reader.get_resource_referenced_by(ResourceId(read.resource_id), read.motivation)
            assert [str(each.id) for each in linking] == read.answers
        case GraphStoreCasesConnections():
            connections = await reader.get_resource_connections(ResourceId(read.resource_id))
            answered = {
                str(each.target_resource.id): (sorted(str(by.id) for by in each.annotations), each.bidirectional) for each in connections
            }
            # One connection for each resource linked to.
            assert len(answered) == len(connections)
            assert answered == {to: (sorted(each.annotations), each.bidirectional) for to, each in read.answers.items()}
        case GraphStoreCasesEntityTypesCounted():
            counted = await reader.get_entity_type_stats()
            assert [(each.type, each.count) for each in counted] == [(each.type, each.count) for each in read.answers]
        case _:
            assert_never(read)


async def _annotation_read(store: GraphDatabase, read: GraphStoreCasesAnnotationRead) -> None:
    """The store's own read of an annotation, which a reader has none of."""
    held = await store.get_annotation(AnnotationId(read.annotation_id))
    assert (None if held is None else written(held)) == read.answers


class GraphStoreCases(GraphContract):
    """The table's cases, and the contract's. A store's own test module subclasses this, and says how its store is made
    and what else reads a graph it wrote."""

    def readers(self) -> list[GraphReader]:
        """The readers, besides the store itself, that make each read of a graph the store wrote. Not yet connected."""
        raise NotImplementedError

    @pytest.mark.parametrize("case", [pytest.param(case, id=case.why) for case in CASES])
    def test_a_store_answers_as_the_table_says(self, case: GraphStoreCasesCasesItem) -> None:
        async def whole() -> None:
            store = self.make()
            readers = self.readers()
            await store.connect()
            try:
                await store.clear_database()
                for write in case.writes:
                    await _write(store, write)
                for reader in readers:
                    await reader.connect()
                for read in case.reads:
                    if isinstance(read, GraphStoreCasesAnnotationRead):
                        await _annotation_read(store, read)
                        continue
                    for reader in (store, *readers):
                        await _read(reader, read)
            finally:
                for reader in readers:
                    await reader.disconnect()
                await store.clear_database()
                await store.disconnect()

        run(whole())
