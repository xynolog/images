# xynolog-graph-drivers

The implementations of [`xynolog-graph`](../graph/README.md)'s traits, and
the factory that makes the store or the reader a service's configuration
names.

**Not published.** It is a crate of this workspace. A service's binary is
its only crate that depends on this one: its logic names `xynolog-graph`'s
traits alone. A configuration that names a store this build was made
without is refused, with the name of that store's feature.

| Module | What it is |
|---|---|
| `memory` | The graph in the process's memory, held to the same table as every store: for tests, and for no deployment |
| `neo4j` | The graph in a Neo4j (feature `neo4j`, on by default): a store and a reader, over Bolt or the Query API |
| `gremlin` | The graph in a Gremlin server (feature `janusgraph`, on by default): its statements, a store and a reader |
| `janusgraph` | The way to a JanusGraph's Gremlin server, over HTTP, and nothing else |
| `race` | Sending again what a server rolled back because it lost a race with another write: how many times, and how long between, for both servers |
| `factory` | The store and the reader of a `GraphConfig`. Neither dials anything until it is connected. A reader has the reads and no write, and hands out nothing that writes |

## Features

| Feature | Default | What it builds |
|---|---|---|
| `neo4j` | on | The Neo4j store and reader, with what they reach a Neo4j by: `reqwest` with TLS, `xynolog-bolt`, and tokio's timer |
| `janusgraph` | on | The JanusGraph store and reader, with what they reach a JanusGraph by: `reqwest`, over plain HTTP, and tokio's timer |

With no feature the crate is the memory store and the factory, and links no
HTTP crate and no Bolt client; with `janusgraph` alone it links no TLS and
no Bolt client (`scripts/check-dependency-boundaries.sh`).

A binary that links the Neo4j store installs a rustls crypto provider before
it makes one: reqwest and Bolt's TLS take the process's provider.

## A deleted resource

In a Neo4j and in a JanusGraph, deleting a resource takes the annotations on
it and leaves it a stub: its id and the mark, which no read answers, and
which storing the resource fills in. It is left whether or not anything
links to it, because that cannot be decided as it is deleted: a link another
writer has written and not committed is not seen, and would be lost with the
node. So what links to a resource is followed to it again once it is stored,
whenever the link was written.

## Neo4j

The address's scheme picks the connection: `bolt://` and `bolt+s://` are
Bolt, plain and over TLS, through [`xynolog-bolt`](../bolt/README.md);
`http://` and `https://` are the server's Query API. An address without a
port takes 7687 for Bolt, and 80 or 443 for the Query API, the ports the
launcher probes. The Cypher is written once and carried by either: every
answer is asked for as plain values, so it reads the same off both.

The password is never the configuration's: the configuration names where
it is (`passwordEnv`), and the factory is handed it. An address that holds
a user or a password is refused. A refusal names the member, `graph.uri`, and
what was expected of it, and never what was written there.

When the store connects it makes the schema Protocol's graph schema table
states, from `xynolog_graph::schema`: for each kind of node a constraint
that keeps its key unique (an entity type's `name` among them), and an
index on each lookup. Each is made only if nothing equivalent is there, so
a database whose schema another store made under other names is taken as
it is. A reader makes nothing.

A listing is filtered, ranked, ordered and paged in the database, by the
rules `xynolog_graph::listing` states; a resource's date orders it by the
instant it names, whatever offset it is written at. Every write is one
statement, but an annotation's update: a read, and the write the codec
computes from it, in one transaction, rolled back where the codec refuses.

Where two transactions each wait for a lock the other holds, Neo4j cancels
one and rolls it back. Two resources that link to each other and are deleted
at once do that nearly every time. The store makes that transaction again
from its start, over either connection, a bounded number of times, after a
wait that grows (`race.rs`). When they are spent, the error is what Neo4j
said. Nothing else is sent again: no other failure, even one Neo4j says to
try again, and no request whose answer never came, which may have been
written.

## JanusGraph

The store and the reader send Gremlin to the server at the configuration's
`host` and `port`: `POST /gremlin`, over plain HTTP, so the server's
channelizer must serve HTTP. The host is a name or an address, an IPv6 one
in brackets or without. Any other is refused, one with a port beside it
among them, naming the member, `graph.host`, and never what was written
there. Each statement is `gremlin-lang`, written once in
`gremlin/statements.rs` with every value written into it by
`gremlin/literal.rs`, and answers plain values, never an element: a
JanusGraph that answers one leaves the transaction that read it open. A
request is one transaction, whatever traversals it holds.

A vertex is found by its kind's key, never by the id the server gives it,
and the codec's `id` is kept as `identifier`. Every write finds a vertex or
makes it (`fold().coalesce(unfold(), addV(…))`), so it does the same thing
twice. One that lost a race with another is sent again, as often as Neo4j's
is: one whose lock JanusGraph could not take, and one its storage cancelled,
to break a deadlock or since it waited too long for a lock. The statement
that makes the indexes is not sent again once cancelled, since it may have
made them. Any other failure is the store's answer at once.

When the store connects it holds the graph to its indexes, derived from
Protocol's graph schema table (`gremlin/indexes.rs`): a unique composite
index, with a lock, on each kind of node's key, which is what keeps two
writers at once from making two vertices of one key; and a plain one on
each lookup a read finds by a value equal to it, which of the table's
lookups are an annotation's `resourceId` and a turn's `conversationId`. It
makes those the graph
lacks where the graph holds nothing, and refuses a graph that holds data
without them, naming them: JanusGraph indexes only what is written after an
index is made. An index that is not enabled, or not as the store makes it,
is refused by name. A reader makes nothing.

The first connection to a JanusGraph that holds nothing takes some seconds:
it ends once the server has taken in the indexes it made, since JanusGraph
1.2.0 can leave a transaction open for good where a request closes while it
does (`gremlin/indexes.rs`).

A listing, the order annotations are answered in, the one that what refers
to a resource is, and the count of entity types are
`xynolog_graph::listing`'s, from what the graph holds, as the
memory store answers them.

## Tests

- `tests/memory.rs` runs Protocol's `graph/store-cases.json`
  (`tests/store_cases/`) against the memory store. The runner takes a store
  and the readers of what it writes, so each store of a database runs the
  same cases against a real one.
- `tests/factory.rs` has one case for each kind of configuration, and for
  each kind this build was made without.
- The Neo4j modules' unit tests hold the address, the values each
  connection sends and reads, the Query API's answers as Neo4j 5 gives
  them, and the schema statements, which are derived from the table.
- `tests/neo4j.rs` holds which writes the Neo4j store sends again, over each
  connection, against a stand-in that answers as Neo4j 5 did: one cancelled
  to break a deadlock; an update, from its read; one cancelled every time,
  until the store gives up; and, once each, one that failed for another
  cause and one never answered.
- `examples/neo4j_live.rs` is the live leg (`make test-neo4j-live`, CI's
  `neo4j-live` job), against the launcher's Neo4j: the store table with the
  store over each connection and readers over both; the schema the store
  makes, made once, and one made under other names taken as it is; that a
  reader makes nothing; that what the store writes is the table's labels,
  types and stub, each node its codec's row; a listing, annotations, and what
  refers to a resource, by instant; that an update the codec refuses leaves no transaction open; that
  two resources that link to each other and are deleted at once are both
  deleted; and that a resource deleted as it is stored and linked to fails
  neither writer, and keeps the link.
- The Gremlin modules' unit tests hold the literal writer, the statements,
  the answers as JanusGraph's typed GraphSON 3.0 gives them, the indexes,
  which are derived from the table with each lookup decided by name, and
  the address.
- `tests/janusgraph.rs` holds which statements the JanusGraph store sends
  again, against a stand-in server that answers with each kind of
  cancellation as JanusGraph gave it.
- `examples/janusgraph_live.rs` is the live leg (`make
  test-janusgraph-live`, CI's `janusgraph-live` job), against two
  JanusGraphs, the image `scripts/test-janusgraph-live.sh` pins by its
  digest: the store table with the store and a reader; that a reader makes
  nothing; that a JanusGraph holding data without the store's indexes is
  refused, naming them; the indexes the store makes, made once, and taken in
  by the server once the store is connected; that what the store writes is
  the table's labels, edge labels and stub, each vertex its codec's row;
  that writers at once leave one vertex of each key; that a resource rebuilt
  as it is linked to keeps the link; that each index serves its lookup, by
  `profile()`; a property test that any text is written into a statement and
  read back as itself; and that no transaction is left open.
