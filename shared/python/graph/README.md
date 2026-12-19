# xynolog-graph

[![codecov](https://codecov.io/gh/xynolog/images/graph/badge.svg?component=python-graph)](https://app.codecov.io/gh/xynolog/images/components)

The graph databases [Xynolog][xynolog]'s Python services read, behind one
interface: what the graph holds of a resource and of an annotation, and the
questions only a graph answers.

It is for whoever writes a Xynolog service in Python that reads the graph:
the Librarian does. The Weaver keeps the graph, and is written in Rust. A
program that only reads and writes a knowledge base needs the SDK,
[`xynolog`][sdk-python], and not this package.

It runs on asyncio and requires Python 3.12 or later. It is checked by
`mypy --strict` and by `pyright` in strict mode, and ships its types
(`py.typed`).

## What an install has

The package alone has the interface, the codec and the store that holds its
graph in the process. Its dependencies are `xynolog` and `pydantic`.

The client a reader asks its database through is not required. It comes with
the extra named for the database, and is imported only when that database's
reader is asked for:

| Database | Install | What the extra brings | Run against a server |
| --- | --- | --- | --- |
| `memory` | `xynolog-graph` | Nothing: the graph is in the process | It needs none |
| `neo4j` | `xynolog-graph[neo4j]` | Neo4j's `neo4j` client | Yes: every case of the graph store table |
| `janusgraph` | `xynolog-graph[janusgraph]` | Apache TinkerPop's `gremlinpython` | **Never** |

An image built for one database installs that database's extra alone. One
that may be configured for any database installs every extra. Asked for a
reader whose client is not installed, `create_graph_reader` raises a
`ModuleNotFoundError` that names the extra to install.

**The JanusGraph reader does not read the graph the Weaver keeps in a
JanusGraph.** It asks for other names than the Weaver keeps, over another
transport, and is tested against a fake client alone. Its module's first
lines say what it is known to get wrong.

## A first use

A reader is made from what a service's configuration document states of its
graph database (`GraphConfig`), and reaches the database when it is
connected. A password is never in the document: the document names the
environment variable that holds it, and whoever reads the environment hands
the password over. Neo4j's reader speaks Bolt, at a `bolt://` or `bolt+s://`
uri, and refuses one at the server's Query API (`http://` or `https://`)
when it is made. It refuses one that holds a user, a password or a query
then too. A refusal names the member, `graph.uri`, and never what was
written there.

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

A reader has the six reads a service makes and nothing that writes, and it
makes nothing in its database: connecting one to a Neo4j makes no constraint
and no index. A read of a database nobody has written to yet answers
nothing. What `create_graph_reader` answers for each kind of database:

| Kind | The reader | What connecting it does |
| --- | --- | --- |
| `neo4j` | `Neo4jGraphReader` | Asks the database for an answer |
| `janusgraph` | `JanusGraphReader` | Asks the server one traversal that reads |
| `memory` | `MemoryGraphDatabase` | Nothing: it is a graph of its own, which holds nothing |

## What is where

Every name is imported from the module that has it. The package's root
exports nothing.

- `xynolog_graph.interface`: `GraphReader`, the protocol every reader is
  (`connect`, `disconnect`, `get_resource`, `list_resources`,
  `get_resource_annotations`, `get_resource_referenced_by`,
  `get_resource_connections`, `get_entity_type_stats`); `GraphDatabase`, the
  protocol the store in memory is: a reader's members, `is_connected`, the
  writes (`create_resource`, `update_resource`, `delete_resource`,
  `create_annotation`, `update_annotation`, `delete_annotation`,
  `clear_database`) and one more read (`get_annotation`); and what their
  members take and answer.
- `xynolog_graph.codec`: how a resource and an annotation become stored
  properties and back, and `intended_graph_annotation`, which says what the
  graph is to hold of an annotation.
- `xynolog_graph.factory`: `create_graph_reader`, which makes the reader a
  service's configuration document names.
- `xynolog_graph.neo4j`, `xynolog_graph.janusgraph`: one reader each.
- `xynolog_graph.memory`: the store that holds its graph in the process, for
  tests.

## What the graph holds

The graph is a projection of a knowledge base's record, and not a copy of
it: it holds what the questions that cross documents need. What is stored of
an annotation and of a resource, what each stored thing is called, which are
required and what is refused are stated once, in
[`protocol/specs/src/graph/codec-cases.json`][codec-cases], and every implementation
of the codecs runs that table. A store keeps its own dialect and decides
nothing about the shape.

What a graph answers after a history of writes is stated once too, in
[`protocol/specs/src/graph/store-cases.json`][store-cases]. The store in
memory runs every case of it. So does the neo4j reader, against a real neo4j
that holds the graph each history leaves, put there in the shape
[`protocol/specs/src/graph/schema.json`][schema] states.

A store is given what the record says and reads no clock of its own. Every
date in the graph is one an event carried.

## Testing it

```sh
uv sync --locked
uv run pytest                       # needs no database
uv run pytest tests/neo4j_live.py   # against a real neo4j
```

The second run is told where a neo4j is by `NEO4J_HOST`, and its password by
`NEO4J_PASSWORD`. It fails, and is not skipped, without the two. It empties
that database before each case, and refuses one that has a constraint or an
index of somebody else's.

[xynolog]: https://github.com/xynolog/images
[sdk-python]: https://github.com/xynolog/sdk/tree/main/python
[codec-cases]: https://github.com/xynolog/protocol/blob/main/definitions/tables/graph/codec_cases.ml
[store-cases]: https://github.com/xynolog/protocol/blob/main/definitions/tables/graph/store_cases.ml
[schema]: https://github.com/xynolog/protocol/blob/main/definitions/tables/graph/schema.ml
