"""The janusgraph reader on a client that keeps no graph: what it asks a server, and what it makes of an answer.

The reader has never run against a server, and it does not here. What is
under test is its own code: the traversals it asks, and that what it is
answered goes through the codec. Whether JanusGraph takes these scripts, and
answers them in these shapes, no case here can say.
"""

from collections.abc import Awaitable, Callable, Mapping, Sequence

import pytest
from aio import run
from given import annotation, link, resource, tag
from gremlin_stores import (
    ON,
    RESOURCE,
    RESOURCE_WITHOUT_STORAGE,
    SOURCE_ONLY,
    TO,
    FakeGremlin,
    alone,
    replacing_the_client,
    table,
    vertex,
    without_the_library,
)
from xynolog.identifiers import AnnotationId, ResourceId
from xynolog.model import written
from xynolog.types import Annotation

from xynolog_graph.codec import decode_annotation, encode_annotation, encode_resource
from xynolog_graph.janusgraph import JanusGraphReader

READ_RESOURCE = "g.V().has('Resource', 'id', rid).valueMap()"
READ_ANNOTATIONS = "g.V().hasLabel('Annotation').has('resourceId', rid).valueMap()"
READ_TAGS = "g.V().has('Annotation', 'id', aid).out('TAGGED_AS').has('EntityType').values('name')"
REFERENCES_ON = "g.V().hasLabel('Annotation').has('resourceId', rid).has('type', stored).valueMap()"


def held[T](scenario: Callable[[JanusGraphReader], Awaitable[T]]) -> T:
    """What `scenario` answers, run against a connected reader."""

    async def whole() -> T:
        reader = JanusGraphReader(host="graph.example", port=8182)
        await reader.connect()
        try:
            return await scenario(reader)
        finally:
            await reader.disconnect()

    return run(whole())


# ── Connecting ─────────────────────────────────────────────────────────


def test_it_asks_through_one_connection_at_the_address_it_was_given_and_closes_it(monkeypatch: pytest.MonkeyPatch) -> None:
    fake = replacing_the_client(monkeypatch)

    async def scenario(reader: JanusGraphReader) -> None:
        del reader

    held(scenario)
    assert fake.opened == [("ws://graph.example:8182/gremlin", "g", 1)]
    assert fake.asked == [("g.V().limit(1)", {})]
    assert fake.closed == 1


def test_without_the_clients_library_the_reader_fails_naming_its_extra_and_the_in_memory_store_is_made() -> None:
    said = (
        "The janusgraph reader needs Apache TinkerPop's `gremlinpython` client, which is not installed. "
        "It comes with the extra: install `xynolog-graph[janusgraph]`."
    )
    assert alone(without_the_library("janusgraph")).splitlines() == [
        f"ModuleNotFoundError | gremlin_python | ModuleNotFoundError | {said}",
        "False",
    ]


# ── A read ─────────────────────────────────────────────────────────────


def test_a_read_takes_the_first_of_each_propertys_values_and_decodes_through_the_codec(monkeypatch: pytest.MonkeyPatch) -> None:
    fake = replacing_the_client(monkeypatch)
    given = annotation(AnnotationId("ann-read"), ON, "linking", body=[tag("Place"), tag("Person"), link(TO)])
    properties = encode_annotation(given)
    # A resource as a server may hand one back: its list as the JSON string it was kept as, and its boolean as text.
    kept: dict[str, object] = {**encode_resource(RESOURCE), "entityTypes": '["Place"]', "archived": "true"}
    fake.answers = table(
        {
            READ_ANNOTATIONS: [{**vertex(properties), "modified": [], "generator": [None]}],
            READ_TAGS: ["Place", "", "Person"],
            READ_RESOURCE: [vertex(kept)],
        }
    )

    async def scenario(reader: JanusGraphReader) -> None:
        assert await reader.get_resource_annotations(ON) == [decode_annotation(properties, ["Place", "Person"])]
        assert fake.bound(READ_ANNOTATIONS) == [{"rid": "res-1"}]
        assert fake.bound(READ_TAGS) == [{"aid": "ann-read"}]

        assert await reader.get_resource(ON) == RESOURCE.model_copy(update={"archived": True})
        assert fake.bound(READ_RESOURCE) == [{"rid": "res-1"}]

    held(scenario)


def test_a_resource_with_no_storage_location_reads_back_with_none(monkeypatch: pytest.MonkeyPatch) -> None:
    fake = replacing_the_client(monkeypatch)
    fake.answers = table({READ_RESOURCE: [vertex(encode_resource(RESOURCE_WITHOUT_STORAGE))]})

    read = held(lambda reader: reader.get_resource(ON))

    assert read == RESOURCE_WITHOUT_STORAGE
    assert read is not None
    assert written(read)["representations"] == [{"mediaType": "text/markdown", "checksum": "sha256:abc", "rel": "original"}]


# ── Connections ────────────────────────────────────────────────────────


def reference(name: str, to: str) -> Annotation:
    return annotation(AnnotationId(name), ON, "linking", target={"source": ON}, body=[link(ResourceId(to))])


def holding(fake: FakeGremlin, references: Sequence[Annotation]) -> None:
    """From here on, the server answers as one that holds three resources and those references.

    Every reference is answered as one on the resource asked about, and a
    resource by the id it is asked for under. No edge is kept, and a
    connection is read along none.
    """
    resources = {name: encode_resource(resource(ResourceId(name), name=name, entityTypes=[])) for name in ("res-1", "res-2", "res-3")}

    def answers(script: str, bindings: Mapping[str, object]) -> list[object]:
        if script == REFERENCES_ON:
            return [vertex(encode_annotation(each)) for each in references]
        if script == READ_RESOURCE:
            return [vertex(row) for name, row in resources.items() if name == bindings["rid"]]
        return []

    fake.answers = answers


def connections_of(fake: FakeGremlin, *references: Annotation) -> tuple[list[str], list[list[str]]]:
    """The resources `res-1` is connected to, and the ids of the annotations of each connection."""
    holding(fake, references)
    connections = held(lambda reader: reader.get_resource_connections(ON))
    assert not [connection for connection in connections if connection.bidirectional]
    return (
        [str(connection.target_resource.id) for connection in connections],
        [[str(linking.id) for linking in connection.annotations] for connection in connections],
    )


def test_a_resources_references_are_asked_for_by_the_type_a_reference_is_stored_with(monkeypatch: pytest.MonkeyPatch) -> None:
    fake = replacing_the_client(monkeypatch)

    held(lambda reader: reader.get_resource_connections(ON))

    # A filter that asked for one value while the codec stores another would match no reference.
    assert fake.bound(REFERENCES_ON) == [{"rid": "res-1", "stored": encode_annotation(SOURCE_ONLY)["type"]}]


def test_a_connection_is_one_for_each_resource_linked_to(monkeypatch: pytest.MonkeyPatch) -> None:
    fake = replacing_the_client(monkeypatch)

    assert connections_of(fake, reference("ann-a", "res-2"), reference("ann-b", "res-3")) == (
        ["res-2", "res-3"],
        [["ann-a"], ["ann-b"]],
    )


def test_every_reference_to_one_resource_is_in_that_resources_connection(monkeypatch: pytest.MonkeyPatch) -> None:
    fake = replacing_the_client(monkeypatch)

    assert connections_of(fake, reference("ann-a", "res-2"), reference("ann-b", "res-3"), reference("ann-c", "res-2")) == (
        ["res-2", "res-3"],
        [["ann-a", "ann-c"], ["ann-b"]],
    )
