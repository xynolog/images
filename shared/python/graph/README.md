# xynolog-graph

[![codecov](https://codecov.io/gh/xynolog/images/graph/badge.svg?component=python-graph)](https://app.codecov.io/gh/xynolog/images/components)

The graph databases [Xynolog][xynolog]'s Python services write and read,
behind one interface: what the graph holds of a resource and of an
annotation, and the questions only a graph answers.

It is for whoever writes a Xynolog service in Python that keeps the graph or
reads it: the Weaver keeps it, and the Librarian reads it. A program that
only reads and writes a knowledge base needs the SDK,
[`xynolog`][sdk-python], and not this package.

It runs on asyncio and requires Python 3.12 or later. It is checked by
`mypy --strict` and by `pyright` in strict mode, and ships its types
(`py.typed`).

## What an install has

The package alone has the interface, the codec and the store that holds its
graph in the process. Its dependencies are `xynolog` and `pydantic`.

The client a store asks its database through is not required. It comes with
the extra named for the store, and is imported only when that store is asked
for:

| Store | Install | What the extra brings | Run against a server |
| --- | --- | --- | --- |
| `memory` | `xynolog-graph` | Nothing: the graph is in the process | It needs none |
| `neo4j` | `xynolog-graph[neo4j]` | Neo4j's `neo4j` client | Yes: every case of the graph store table |
| `janusgraph` | `xynolog-graph[janusgraph]` | Apache TinkerPop's `gremlinpython` | **Never** |

An image built for one database installs that store's extra alone. One that
may be configured for any database installs every extra. Asked for a store
or a reader whose client is not installed, `create_graph_database` and
`create_graph_reader` raise a `ModuleNotFoundError` that names the extra to
install.

**The JanusGraph store is kept as a reminder of other kinds of graph
database, and nothing is known of it against a server.** It is tested
against a fake client alone. Its module's first lines say what it is known
to get wrong.

## A first use

A store is made from what a service's configuration document states of its
graph database (`GraphConfig`), and reaches the database when it is
connected. A password is never in the document: the document names the
environment variable that holds it, and whoever reads the environment hands
the password over. Neo4j's store and reader speak Bolt, at a `bolt://` or
`bolt+s://` uri, and refuse one at the server's Query API (`http://` or
`https://`) when they are made. They refuse one that holds a user, a
password or a query then too. A refusal names the member, `graph.uri`, and
never what was written there.

```python
from xynolog.types import GraphConfig, ResourceDescriptor
from xynolog_graph.factory import create_graph_database
from xynolog_graph.interface import GraphDatabase


async def stored(config: GraphConfig, password: str | None, resource: ResourceDescriptor) -> GraphDatabase:
    graph = create_graph_database(config, password=password)
    await graph.connect()
    await graph.create_resource(resource)
    return graph
```

A service that only reads the graph is handed a reader. A reader has the six
reads such a service makes and nothing that writes, and it makes nothing in
its database: connecting one to a Neo4j makes no constraint and no index. A
read of a database nobody has written to yet answers nothing.

```python
from xynolog.identifiers import ResourceId
from xynolog.types import GraphConfig, ResourceDescriptor
from xynolog_graph.factory import create_graph_reader


async def read(config: GraphConfig, password: str | None, resource_id: ResourceId) -> ResourceDescriptor | None:
    graph = create_graph_reader(config, password=password)
    await graph.connect()
    try:
        return await graph.get_resource(resource_id)
    finally:
        await graph.disconnect()
```

What `create_graph_reader` answers for each kind of database:

| Kind | The reader | What connecting it does |
| --- | --- | --- |
| `neo4j` | `Neo4jGraphReader` | Asks the database for an answer. No schema statement is run |
| `janusgraph` | The store, handed over as a reader | Asks the server one traversal that reads |
| `memory` | The store, handed over as a reader | Nothing: it is a graph of its own, which holds nothing |

## What is where

Every name is imported from the module that has it. The package's root
exports nothing.

- `xynolog_graph.interface`: `GraphReader`, the protocol every reader is
  (`connect`, `disconnect`, `get_resource`, `list_resources`,
  `get_resource_annotations`, `get_resource_referenced_by`,
  `get_resource_connections`, `get_entity_type_stats`); `GraphDatabase`, the
  protocol every store is, which is a reader's members, `is_connected`, the
  writes (`create_resource`, `update_resource`, `delete_resource`,
  `create_annotation`, `update_annotation`, `delete_annotation`,
  `clear_database`) and one more read (`get_annotation`); and what their
  members take and answer.
- `xynolog_graph.codec`: how a resource and an annotation become stored
  properties and back, and `intended_graph_annotation`, which says what the
  graph is to hold of an annotation.
- `xynolog_graph.factory`: `create_graph_database` and `create_graph_reader`,
  which make the store and the reader a service's configuration document
  names.
- `xynolog_graph.neo4j`: `Neo4jGraphDatabase`, which makes its constraints
  and its indexes when it connects, and `Neo4jGraphReader`, which makes
  nothing.
- `xynolog_graph.memory`, `xynolog_graph.janusgraph`: one store each, and
  so a reader too.

## What the graph holds

The graph is a projection of a knowledge base's record, and not a copy of
it: it holds what the questions that cross documents need. What is stored of
an annotation and of a resource, what each stored thing is called, which are
required and what is refused are stated once, in
[`protocol/specs/src/graph/codec-cases.json`][codec-cases], and every implementation
of the codecs runs that table. A store keeps its own dialect and decides
nothing about the shape.

What every store answers after a history of writes is stated once too, in
[`protocol/specs/src/graph/store-cases.json`][store-cases]: the store in
memory and the neo4j store against a real neo4j run every case of it.

A store is given what the record says and reads no clock of its own. Every
date in the graph is one an event carried.

## Testing it

```sh
uv sync --locked
uv run pytest                       # needs no database
uv run pytest tests/neo4j_live.py   # against a real neo4j
```

The second run is told where a neo4j is by `NEO4J_HOST`, and its password by
`NEO4J_PASSWORD`. It fails, and is not skipped, without the two. It clears
that database before and after each case. The reader's cases also drop the
constraints and the indexes a store makes, and a store that connects makes
them again.

[xynolog]: https://github.com/xynolog/images
[sdk-python]: https://github.com/xynolog/sdk/tree/main/python
[codec-cases]: https://github.com/xynolog/protocol/blob/main/definitions/tables/graph/codec_cases.ml
[store-cases]: https://github.com/xynolog/protocol/blob/main/definitions/tables/graph/store_cases.ml
